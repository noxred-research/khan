//! Closed, offline private source graphs. No process, network or build-hook authority.
use crate::{
    digest::sha256_hex,
    modules::{self, CheckedPackage, ModuleDiagnostic, ModuleLimits, ModuleSource},
    source::{Diagnostic, Span},
    tooling,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

#[path = "package_derived.rs"]
mod derived;
#[path = "package_shared_identity.rs"]
mod shared_identity;
pub use derived::{DerivedEvidence, DerivedInput, DerivedModule};

fn error(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, Span::default())
}
fn io_error(action: &str, e: std::io::Error) -> Diagnostic {
    error("P202", format!("{action}: {e}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetProfile {
    Reference,
    NativeLlvm,
    NativeMlir,
    Wasm,
    CheckedJit,
    WasmSharedLocal,
    WasmSharedAtomic,
}
impl TargetProfile {
    pub fn name(self) -> &'static str {
        match self {
            Self::Reference => "reference-0",
            Self::NativeLlvm => "native-llvm-experimental-0",
            Self::NativeMlir => "native-mlir-0",
            Self::Wasm => "wasm-scalar-resource-0",
            Self::CheckedJit => "checked-jit-experimental-0",
            Self::WasmSharedLocal => "wasm32-local-shared-v1",
            Self::WasmSharedAtomic => "wasm32-atomic-shared-v1",
        }
    }
    pub fn is_wasm(self) -> bool {
        matches!(
            self,
            Self::Wasm | Self::WasmSharedLocal | Self::WasmSharedAtomic
        )
    }
    pub fn is_shared_wasm(self) -> bool {
        matches!(self, Self::WasmSharedLocal | Self::WasmSharedAtomic)
    }
    fn shared_artifact_abi(self) -> &'static str {
        match self {
            Self::Reference => shared_identity::REFERENCE_ABI,
            Self::NativeLlvm | Self::NativeMlir => crate::native::SHARED_NATIVE_ABI_ID,
            Self::CheckedJit => crate::native::SHARED_CHECKED_JIT_ABI_ID,
            Self::Wasm => "unsupported-shared-wasm",
            Self::WasmSharedLocal => "khan-shared-wasm32-checked-local-v1",
            Self::WasmSharedAtomic => "khan-shared-wasm32-checked-atomic-v1",
        }
    }
    fn returned_loan_artifact_abi(self) -> &'static str {
        match self {
            Self::Reference => "reference-returned-loans-0",
            Self::NativeLlvm => "returned-loans-native-v2",
            Self::Wasm => "returned-loans-wasm-v2",
            Self::NativeMlir => "returned-loans-mlir-v2",
            Self::CheckedJit => "unsupported-returned-loans-package-jit",
            Self::WasmSharedLocal | Self::WasmSharedAtomic => {
                "unsupported-nonshared-wasm-shared-target"
            }
        }
    }
    fn text_artifact_abi(self) -> &'static str {
        match self {
            Self::Reference => "reference-text-bytes-0",
            Self::NativeLlvm => "octets-native-0",
            Self::Wasm => "text-bytes-wasm-0",
            Self::NativeMlir => "unsupported-text-bytes-mlir-0",
            Self::CheckedJit => "unsupported-text-package-jit",
            Self::WasmSharedLocal | Self::WasmSharedAtomic => {
                "unsupported-nonshared-wasm-shared-target"
            }
        }
    }
    fn record_artifact_abi(self, storage: Option<&StorageContract>) -> &'static str {
        if storage.is_some_and(StorageContract::is_partial) {
            return match self {
                Self::Reference => "reference-data-0",
                Self::NativeLlvm => "partial-records-native-0",
                Self::Wasm => "partial-records-wasm-0",
                Self::NativeMlir => "unsupported-partial-mlir-0",
                Self::CheckedJit => "unsupported-partial-package-jit",
                Self::WasmSharedLocal | Self::WasmSharedAtomic => {
                    "unsupported-nonshared-wasm-shared-target"
                }
            };
        }
        match self {
            Self::Reference => "reference-data-0",
            Self::NativeLlvm => "native-llvm-internal-records-0",
            Self::NativeMlir => "unsupported-data-mlir-0",
            Self::CheckedJit => "unsupported-data-package-jit",
            Self::Wasm if storage.is_some() => "owning-records-wasm-0",
            Self::Wasm => "copy-records-wasm-0",
            Self::WasmSharedLocal | Self::WasmSharedAtomic => {
                "unsupported-nonshared-wasm-shared-target"
            }
        }
    }
}
#[derive(Clone, Debug)]
pub struct BuildIdentity {
    compiler_sha256: String,
    target: TargetProfile,
}
impl BuildIdentity {
    pub fn new(compiler_sha256: &str, target: TargetProfile) -> Result<Self, Diagnostic> {
        if compiler_sha256.len() != 64
            || !compiler_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(error(
                "P201",
                "compiler identity must be a lowercase SHA-256",
            ));
        }
        Ok(Self {
            compiler_sha256: compiler_sha256.into(),
            target,
        })
    }
    pub fn compiler_sha256(&self) -> &str {
        &self.compiler_sha256
    }
    pub fn target(&self) -> TargetProfile {
        self.target
    }
}
#[derive(Clone, Debug)]
pub struct PackageLimits {
    pub max_packages: usize,
    pub max_dependency_depth: usize,
    pub max_sources: usize,
    pub max_dependencies: usize,
    pub max_directory_entries: usize,
    pub max_directory_depth: usize,
    pub max_manifest_bytes: usize,
    pub max_source_bytes: usize,
    pub max_lock_bytes: usize,
    pub max_total_bytes: usize,
    pub max_output_bytes: usize,
}
impl Default for PackageLimits {
    fn default() -> Self {
        Self {
            max_packages: 64,
            max_dependency_depth: 32,
            max_sources: 128,
            max_dependencies: 256,
            max_directory_entries: 4096,
            max_directory_depth: 64,
            max_manifest_bytes: 16_384,
            max_source_bytes: 1_048_576,
            max_lock_bytes: 2_097_152,
            max_total_bytes: 8_388_608,
            max_output_bytes: 67_108_864,
        }
    }
}
impl PackageLimits {
    fn validate(&self) -> Result<(), Diagnostic> {
        if self.max_packages == 0
            || self.max_packages > 256
            || self.max_dependency_depth == 0
            || self.max_dependency_depth > 128
            || self.max_sources == 0
            || self.max_sources > 1024
            || self.max_dependencies > 4096
            || self.max_directory_entries == 0
            || self.max_directory_entries > 65_536
            || self.max_directory_depth == 0
            || self.max_directory_depth > 128
            || self.max_manifest_bytes == 0
            || self.max_manifest_bytes > 65_536
            || self.max_source_bytes == 0
            || self.max_source_bytes > 4_194_304
            || self.max_lock_bytes == 0
            || self.max_lock_bytes > 4_194_304
            || self.max_total_bytes == 0
            || self.max_total_bytes > 67_108_864
            || self.max_output_bytes == 0
            || self.max_output_bytes > 67_108_864
        {
            return Err(error("P200", "package limits outside bounded profile"));
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Manifest,
    Source,
    Lock,
    /// Binary-capable generator evidence (macro receipt, request, manifest and
    /// span map) bound to a derived module. Never compiled and never a module source.
    Evidence,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct FileId {
    device: u64,
    inode: u64,
}
#[cfg(unix)]
fn file_id(meta: &fs::Metadata) -> FileId {
    use std::os::unix::fs::MetadataExt;
    FileId {
        device: meta.dev(),
        inode: meta.ino(),
    }
}
#[cfg(not(unix))]
fn file_id(_: &fs::Metadata) -> FileId {
    FileId {
        device: 0,
        inode: 0,
    }
}

#[derive(Clone, Debug)]
enum Content {
    Text(String),
    Binary(Vec<u8>),
}
#[derive(Clone, Debug)]
pub struct InputFile {
    path: PathBuf,
    relative: String,
    content: Content,
    sha256: String,
    kind: InputKind,
    id: FileId,
}
impl InputFile {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn relative_path(&self) -> &str {
        &self.relative
    }
    pub fn bytes(&self) -> &[u8] {
        match &self.content {
            Content::Text(text) => text.as_bytes(),
            Content::Binary(bytes) => bytes,
        }
    }
    /// UTF-8 text of manifest, source and lock inputs; empty for binary evidence.
    pub fn text(&self) -> &str {
        match &self.content {
            Content::Text(text) => text,
            Content::Binary(_) => "",
        }
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn kind(&self) -> InputKind {
        self.kind
    }
}

// Linux /proc/self/fd names address directory handles that remain open. Each
// actual untrusted component is opened with O_NOFOLLOW, including directories;
// a parent rename/symlink replacement cannot redirect subsequent lookups.
#[derive(Debug)]
struct Anchor {
    path: PathBuf,
    directory: File,
    id: FileId,
}
#[cfg(target_os = "linux")]
fn open_child(
    parent: &File,
    name: &std::ffi::OsStr,
    directory: bool,
    write_new: bool,
) -> Result<File, Diagnostic> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
    let path = PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd())).join(name);
    let mut options = OpenOptions::new();
    options.custom_flags(0x20000 | 0x800 | if directory { 0x10000 } else { 0 });
    if write_new {
        options.write(true).create_new(true);
    } else {
        options.read(true);
    }
    let file = options
        .open(&path)
        .map_err(|e| io_error("no-follow component open", e))?;
    let metadata = file
        .metadata()
        .map_err(|e| io_error("component metadata", e))?;
    if directory && !metadata.is_dir() || !directory && !metadata.is_file() {
        return Err(error(
            "P202",
            "input/output must have the declared regular-file/directory kind",
        ));
    }
    Ok(file)
}
#[cfg(not(target_os = "linux"))]
fn open_child(_: &File, _: &std::ffi::OsStr, _: bool, _: bool) -> Result<File, Diagnostic> {
    Err(error(
        "P202",
        "private package filesystem profile currently requires Linux",
    ))
}
#[cfg(target_os = "linux")]
fn descriptor_path(file: &File) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}
#[cfg(not(target_os = "linux"))]
fn descriptor_path(_: &File) -> PathBuf {
    PathBuf::new()
}
#[cfg(target_os = "linux")]
fn anonymous_output(parent: &File, executable: bool) -> Result<File, Diagnostic> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_TMPFILE | libc::O_CLOEXEC)
        .open(descriptor_path(parent))
        .map_err(|e| {
            error(
                "P206",
                format!("unnamed staging unavailable; filesystem must support O_TMPFILE: {e}"),
            )
        })?;
    if !file
        .metadata()
        .map_err(|e| io_error("unnamed file metadata", e))?
        .is_file()
    {
        return Err(error("P206", "unnamed output is not a regular file"));
    }
    file.set_permissions(fs::Permissions::from_mode(if executable {
        0o700
    } else {
        0o600
    }))
    .map_err(|e| io_error("set owned output permissions", e))?;
    Ok(file)
}
#[cfg(not(target_os = "linux"))]
fn anonymous_output(_: &File, _: bool) -> Result<File, Diagnostic> {
    Err(error(
        "P206",
        "FD-bound package installation currently requires Linux",
    ))
}
#[cfg(target_os = "linux")]
fn install_descriptor(
    file: &File,
    parent: &File,
    name: &std::ffi::OsStr,
) -> Result<(), Diagnostic> {
    use std::{
        ffi::CString,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
    };
    let source = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .expect("numeric descriptor path");
    let destination =
        CString::new(name.as_bytes()).map_err(|_| error("P206", "output name contains NUL"))?;
    // SAFETY: both live File owners retain these descriptors for the call; both
    // C strings are terminated and live. The maintained libc ABI supplies the
    // platform constants/prototype. Following the proc descriptor reference
    // binds the opened inode; no mutable staging pathname is looked up. linkat
    // fails when the destination already exists and never replaces it.
    let status = unsafe {
        libc::linkat(
            libc::AT_FDCWD,
            source.as_ptr(),
            parent.as_raw_fd(),
            destination.as_ptr(),
            libc::AT_SYMLINK_FOLLOW,
        )
    };
    if status != 0 {
        return Err(error(
            "P206",
            format!(
                "FD-bound new-only install failed: {}",
                std::io::Error::last_os_error()
            ),
        ));
    }
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn install_descriptor(_: &File, _: &File, _: &std::ffi::OsStr) -> Result<(), Diagnostic> {
    Err(error(
        "P206",
        "FD-bound package installation currently requires Linux",
    ))
}

impl Anchor {
    fn open(path: &Path) -> Result<Self, Diagnostic> {
        if !path.is_absolute() {
            return Err(error(
                "P202",
                "workspace/output root must be explicit and absolute",
            ));
        }
        let mut directory = File::open("/").map_err(|e| io_error("open filesystem root", e))?;
        for component in path.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => directory = open_child(&directory, name, true, false)?,
                _ => return Err(error("P202", "root path must not contain traversal")),
            }
        }
        let id = file_id(
            &directory
                .metadata()
                .map_err(|e| io_error("workspace identity", e))?,
        );
        Ok(Self {
            path: path.into(),
            directory,
            id,
        })
    }
    fn verify(&self) -> Result<(), Diagnostic> {
        if Self::open(&self.path)?.id != self.id {
            return Err(error("P202", "workspace root was replaced"));
        }
        Ok(())
    }
    fn directory(&self, relative: &str) -> Result<File, Diagnostic> {
        let mut current = self
            .directory
            .try_clone()
            .map_err(|e| io_error("retain directory handle", e))?;
        if relative.is_empty() {
            return Ok(current);
        }
        for component in Path::new(relative).components() {
            match component {
                Component::Normal(name) => current = open_child(&current, name, true, false)?,
                _ => return Err(error("P202", "relative directory traversal")),
            }
        }
        Ok(current)
    }
    fn relative(&self, path: &Path) -> Result<String, Diagnostic> {
        if !path.is_absolute() {
            return Err(error(
                "P202",
                "package/lock path must be explicit and absolute",
            ));
        }
        let value = path
            .strip_prefix(&self.path)
            .map_err(|_| error("P202", "path is outside the granted workspace"))?;
        if value.as_os_str().is_empty() {
            return Ok(String::new());
        }
        let value = value
            .to_str()
            .ok_or_else(|| error("P202", "package paths must be UTF-8"))?;
        confined(value)?;
        Ok(value.into())
    }
    fn read(&self, relative: &str, kind: InputKind, limit: usize) -> Result<InputFile, Diagnostic> {
        confined(relative)?;
        let path = Path::new(relative);
        let parent = path.parent().and_then(Path::to_str).unwrap_or("");
        let directory = self.directory(parent)?;
        let mut file = open_child(
            &directory,
            path.file_name()
                .ok_or_else(|| error("P202", "missing filename"))?,
            false,
            false,
        )?;
        let before = file.metadata().map_err(|e| io_error("file metadata", e))?;
        if before.len() > limit as u64 {
            return Err(error(
                "P200",
                "individual package input byte budget exhausted",
            ));
        }
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let read = file
                .read(&mut chunk)
                .map_err(|e| io_error("bounded package input read", e))?;
            if read == 0 {
                break;
            }
            if bytes.len().checked_add(read).is_none_or(|n| n > limit) {
                return Err(error("P200", "package input grew beyond byte budget"));
            }
            bytes
                .try_reserve(read)
                .map_err(|_| error("P200", "package input allocation failed"))?;
            bytes.extend_from_slice(&chunk[..read]);
        }
        let after = file
            .metadata()
            .map_err(|e| io_error("file identity after read", e))?;
        if file_id(&before) != file_id(&after)
            || before.len() != after.len()
            || after.len() != bytes.len() as u64
        {
            return Err(error("P202", "package input changed during read"));
        }
        let sha256 = sha256_hex(&bytes);
        let content = if kind == InputKind::Evidence {
            Content::Binary(bytes)
        } else {
            Content::Text(
                String::from_utf8(bytes)
                    .map_err(|_| error("P201", "package inputs must contain UTF-8"))?,
            )
        };
        Ok(InputFile {
            path: self.path.join(relative),
            relative: relative.into(),
            content,
            sha256,
            kind,
            id: file_id(&after),
        })
    }
}
fn confined(value: &str) -> Result<(), Diagnostic> {
    if value.is_empty()
        || !value.is_ascii()
        || value.bytes().any(|b| b.is_ascii_control())
        || value.contains(['\\', ':', '"'])
        || value
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
        || !Path::new(value)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(error(
            "P202",
            "path must be an unescaped confined relative path",
        ));
    }
    Ok(())
}
fn join(root: &str, path: &str) -> String {
    if root.is_empty() {
        path.into()
    } else {
        format!("{root}/{path}")
    }
}
fn shown(path: &str) -> &str {
    if path.is_empty() { "." } else { path }
}
fn identifier(value: &str) -> bool {
    let mut chars = value.bytes();
    chars
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && chars.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && value.len() <= 64
}
fn string(value: &str) -> Result<String, Diagnostic> {
    let inner = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or_else(|| error("P201", "manifest string requires quotes"))?;
    if !inner.is_ascii()
        || inner.bytes().any(|b| b.is_ascii_control())
        || inner.contains(['"', '\\'])
    {
        return Err(error(
            "P201",
            "manifest escapes/control/non-ASCII strings are unsupported",
        ));
    }
    Ok(inner.into())
}
#[derive(Clone, Debug)]
struct Manifest {
    name: String,
    version: String,
    entry: String,
    sources: BTreeMap<String, String>,
    dependencies: BTreeMap<String, String>,
    legacy: bool,
    schema_version: u8,
    language_profile: crate::check::LanguageProfile,
    generated: BTreeMap<String, derived::Declaration>,
}
pub(crate) fn language_profile_name(profile: crate::check::LanguageProfile) -> &'static str {
    profile.name()
}
fn manifest_language_profile(
    schema_version: u8,
    header: &BTreeMap<String, String>,
) -> Result<crate::check::LanguageProfile, Diagnostic> {
    use crate::check::LanguageProfile;
    let (expected, profile, refusal) = match schema_version {
        7 => (
            "shared-ownership-experiment-0",
            LanguageProfile::SharedOwnershipExperiment0,
            "v7 requires the exact shared ownership language profile",
        ),
        6 => (
            "returned-loans-experiment-0",
            LanguageProfile::ReturnedLoansExperiment0,
            "v6 requires the exact returned-loans language profile",
        ),
        5 => (
            "text-bytes-experiment-0",
            LanguageProfile::TextBytesExperiment0,
            "v5 requires the exact Text/Bytes language profile",
        ),
        4 => (
            "data-types-experiment-0",
            LanguageProfile::DataTypesExperiment0,
            "v4 requires the Data language profile",
        ),
        3 => {
            return match string(&header["language_profile"])?.as_str() {
                "legacy" => Ok(LanguageProfile::Legacy),
                "row-effects-experiment-0" => Ok(LanguageProfile::RowEffectsExperiment0),
                "annotated-generics-experiment-0" => {
                    Ok(LanguageProfile::AnnotatedGenericsExperiment0)
                }
                _ => Err(error("P201", "unsupported package language profile")),
            };
        }
        _ => return Ok(LanguageProfile::Legacy),
    };
    if string(&header["language_profile"])? != expected {
        return Err(error("P201", refusal));
    }
    Ok(profile)
}
fn parse_manifest(text: &str) -> Result<Manifest, Diagnostic> {
    let mut header = BTreeMap::new();
    let mut sources = BTreeMap::new();
    let mut dependencies = BTreeMap::new();
    let mut generated = BTreeMap::new();
    let mut grants = BTreeMap::new();
    let mut tables = BTreeSet::new();
    let mut section = "header";
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        if line.starts_with('[') {
            section = match line {
                "[sources]" => "sources",
                "[dependencies]" => "dependencies",
                "[generated]" => "generated",
                "[grants]" => "grants",
                _ => return Err(error("P201", "unknown manifest table")),
            };
            if !tables.insert(section) {
                return Err(error("P201", "duplicate manifest table"));
            }
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| error("P201", "expected key = value"))?;
        let key = key.trim();
        let value = value.trim();
        let table = match section {
            "header" => {
                if ![
                    "schema_version",
                    "name",
                    "version",
                    "entry",
                    "publish",
                    "language_profile",
                ]
                .contains(&key)
                {
                    return Err(error("P201", "unknown manifest field"));
                }
                &mut header
            }
            "sources" => &mut sources,
            "generated" => &mut generated,
            "grants" => &mut grants,
            _ => &mut dependencies,
        };
        if table.insert(key.to_string(), value.to_string()).is_some() {
            return Err(error("P201", "duplicate manifest field"));
        }
    }
    if header.get("schema_version").map(String::as_str) == Some("1") {
        if !tables.is_empty() {
            return Err(error(
                "P201",
                "v1 package cannot acquire tables/dependencies",
            ));
        }
        let legacy = tooling::validate_manifest(text).map_err(|e| error("P201", e.message))?;
        return Ok(Manifest {
            name: legacy.name,
            version: legacy.version,
            entry: "main".into(),
            sources: BTreeMap::from([("main".into(), legacy.entry)]),
            dependencies: BTreeMap::new(),
            legacy: true,
            schema_version: 1,
            language_profile: crate::check::LanguageProfile::Legacy,
            generated: BTreeMap::new(),
        });
    }
    let schema_version = match header.get("schema_version").map(String::as_str) {
        Some("2") => 2,
        Some("3") => 3,
        Some("4") => 4,
        Some("5") => 5,
        Some("6") => 6,
        Some("7") => 7,
        _ => return Err(error("P201", "unsupported package schema version")),
    };
    if header.len() != if schema_version >= 3 { 6 } else { 5 }
        || (schema_version == 2 && header.contains_key("language_profile"))
        || header.get("publish").map(String::as_str) != Some("false")
        || sources.is_empty()
    {
        return Err(error(
            "P201",
            if schema_version == 7 {
                "v7 requires its exact header fields, private publication and explicit sources"
            } else if schema_version == 6 {
                "v6 requires its exact header fields, private publication and explicit sources"
            } else if schema_version == 5 {
                "v5 requires its exact header fields, private publication and explicit sources"
            } else {
                "v2/v3/v4 require their exact header fields, private publication and explicit sources"
            },
        ));
    }
    let language_profile = manifest_language_profile(schema_version, &header)?;
    let name = string(&header["name"])?;
    let version = string(&header["version"])?;
    let entry = string(&header["entry"])?;
    // Reuse the existing v1 package-name and exact-version contract.
    tooling::validate_manifest(&format!("schema_version = 1\nname = \"{name}\"\nversion = \"{version}\"\nentry = \"src/check.kh\"\npublish = false\n")).map_err(|e|error("P201",e.message))?;
    let mut parsed_sources = BTreeMap::new();
    for (module, path) in sources {
        if !identifier(&module) {
            return Err(error("P201", "invalid module source name"));
        }
        let path = string(&path)?;
        confined(&path)?;
        if !path.ends_with(".kh") && !path.ends_with(".khan") {
            return Err(error(
                "P201",
                "declared source must have .kh or .khan extension",
            ));
        }
        parsed_sources.insert(module, path);
    }
    if !parsed_sources.contains_key(&entry) {
        return Err(error("P201", "entry must name a declared module"));
    }
    let mut parsed_deps = BTreeMap::new();
    for (alias, path) in dependencies {
        if !identifier(&alias) {
            return Err(error("P201", "invalid dependency alias"));
        }
        let path = string(&path)?;
        confined(&path)?;
        parsed_deps.insert(alias, path);
    }
    let generated = derived::parse_declarations(&parsed_sources, generated, grants)?;
    Ok(Manifest {
        name,
        version,
        entry,
        sources: parsed_sources,
        dependencies: parsed_deps,
        legacy: false,
        schema_version,
        language_profile,
        generated,
    })
}
#[derive(Clone, Debug)]
struct Node {
    relative: String,
    manifest: Manifest,
    height: usize,
    derived: BTreeMap<String, DerivedModule>,
}
struct Resolver {
    anchor: Arc<Anchor>,
    limits: PackageLimits,
    nodes: BTreeMap<String, Node>,
    active: BTreeSet<String>,
    roots: BTreeMap<FileId, String>,
    files: BTreeMap<String, InputFile>,
    file_ids: BTreeMap<FileId, String>,
    names: BTreeMap<(String, String), String>,
    total_bytes: usize,
    sources: usize,
    dependencies: usize,
    compiler_sha256: String,
}
impl Resolver {
    fn read(&mut self, path: &str, kind: InputKind) -> Result<(), Diagnostic> {
        if self.files.contains_key(path) {
            return Err(error(
                "P203",
                "one physical source path was declared more than once",
            ));
        }
        let limit = match kind {
            InputKind::Manifest => self.limits.max_manifest_bytes,
            InputKind::Source => self.limits.max_source_bytes,
            InputKind::Lock => self.limits.max_lock_bytes,
            InputKind::Evidence => self.limits.max_source_bytes,
        };
        let file = self.anchor.read(
            path,
            kind,
            limit.min(self.limits.max_total_bytes.saturating_sub(self.total_bytes)),
        )?;
        if self.file_ids.insert(file.id, path.into()).is_some() {
            return Err(error("P203", "physical file alias across package inputs"));
        }
        self.total_bytes = self
            .total_bytes
            .checked_add(file.bytes().len())
            .filter(|n| *n <= self.limits.max_total_bytes)
            .ok_or_else(|| error("P200", "cumulative package byte budget exhausted"))?;
        self.files.insert(path.into(), file);
        Ok(())
    }
    fn visit(&mut self, path: &str, depth: usize) -> Result<usize, Diagnostic> {
        if depth > self.limits.max_dependency_depth {
            return Err(error("P200", "dependency depth budget exhausted"));
        }
        if self.active.contains(path) {
            return Err(error("P204", "dependency graph contains a cycle"));
        }
        if let Some(node) = self.nodes.get(path) {
            if depth + node.height - 1 > self.limits.max_dependency_depth {
                return Err(error("P200", "shared dependency path exceeds depth budget"));
            }
            return Ok(node.height);
        }
        if self.nodes.len() + self.active.len() >= self.limits.max_packages {
            return Err(error("P200", "package count budget exhausted"));
        }
        for other in self.active.iter().chain(self.nodes.keys()) {
            if path.is_empty()
                || other.is_empty()
                || Path::new(path).starts_with(other)
                || Path::new(other).starts_with(path)
            {
                return Err(error(
                    "P203",
                    "package roots must have disjoint nonnested ownership",
                ));
            }
        }
        let dir = self.anchor.directory(path)?;
        let id = file_id(
            &dir.metadata()
                .map_err(|e| io_error("package root identity", e))?,
        );
        if self.roots.insert(id, path.into()).is_some() {
            return Err(error("P203", "package roots alias one physical directory"));
        }
        self.active.insert(path.into());
        let manifest_path = join(path, "Khan.toml");
        self.read(&manifest_path, InputKind::Manifest)?;
        let manifest = parse_manifest(self.files[&manifest_path].text())?;
        if self
            .names
            .insert(
                (manifest.name.clone(), manifest.version.clone()),
                path.into(),
            )
            .is_some()
        {
            return Err(error(
                "P203",
                "same package name/version occurs at different roots",
            ));
        }
        self.dependencies = self
            .dependencies
            .checked_add(manifest.dependencies.len())
            .filter(|n| *n <= self.limits.max_dependencies)
            .ok_or_else(|| error("P200", "dependency edge budget exhausted"))?;
        let mut height = 1;
        for dependency in manifest.dependencies.values() {
            height = height.max(self.visit(dependency, depth + 1)? + 1);
        }
        for source in manifest.sources.values() {
            self.sources += 1;
            if self.sources > self.limits.max_sources {
                return Err(error("P200", "source count budget exhausted"));
            }
            self.read(&join(path, source), InputKind::Source)?;
        }
        let mut derived = BTreeMap::new();
        for (module, declaration) in &manifest.generated {
            derived.insert(
                module.clone(),
                self.bind_derived(path, module, declaration, &manifest)?,
            );
        }
        self.active.remove(path);
        self.nodes.insert(
            path.into(),
            Node {
                relative: path.into(),
                manifest,
                height,
                derived,
            },
        );
        Ok(height)
    }
}

struct ContractDigest {
    hash: sha2::Sha256,
    remaining: usize,
}
impl ContractDigest {
    fn new(domain: &[u8], budget: usize) -> Self {
        use sha2::Digest;
        let mut hash = sha2::Sha256::new();
        hash.update(domain);
        Self {
            hash,
            remaining: budget.saturating_sub(domain.len()),
        }
    }
    fn finish(self) -> String {
        use sha2::Digest;
        self.hash
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}
impl std::fmt::Write for ContractDigest {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        use sha2::Digest;
        self.remaining = self
            .remaining
            .checked_sub(text.len())
            .ok_or(std::fmt::Error)?;
        self.hash.update(text.as_bytes());
        Ok(())
    }
}
fn compilation_storage_limits(m: &ModuleLimits, p: &PackageLimits) -> String {
    let f = &m.frontend;
    let g = &m.generic_limits;
    format!(
        "frontend:{},{},{},{},{},{},{};generic:{},{},{},{},{},{},{};module:{},{},{},{},{};package:{},{},{},{},{},{},{},{},{},{},{}",
        f.max_source_bytes,
        f.max_tokens,
        f.max_depth,
        f.max_steps,
        f.max_functions,
        f.max_locals,
        f.max_stack_items,
        g.max_parameters,
        g.max_instances_per_declaration,
        g.max_instances,
        g.max_depth,
        g.max_specialized_nodes,
        g.max_work,
        g.max_metadata_bytes,
        m.max_modules,
        m.max_imports,
        m.max_total_source_bytes,
        m.max_total_tokens,
        u8::from(m.allow_legacy_root),
        p.max_packages,
        p.max_dependency_depth,
        p.max_sources,
        p.max_dependencies,
        p.max_directory_entries,
        p.max_directory_depth,
        p.max_manifest_bytes,
        p.max_source_bytes,
        p.max_lock_bytes,
        p.max_total_bytes,
        p.max_output_bytes
    )
}
fn text_storage_limits(m: &ModuleLimits, p: &PackageLimits) -> String {
    let mut limits = compilation_storage_limits(m, p);
    limits.push_str(";runtime:reference-1000000-128-128-1048576-4096-16777216,native-wasm-16777216-4096-8388608-1048576-4096-1048576-1048576");
    limits
}
fn shared_storage_limits(m: &ModuleLimits, p: &PackageLimits) -> String {
    let execution = crate::eval::RunLimits::default();
    format!(
        "{};source-sharing:immutable-payloads,explicit-retain,affine-moves,joint-grounded-lifetimes;reference-and-checked-entry:steps-{},call-depth-{},control-frames-{},output-bytes-{},stack-values-{},heap-bytes-{};native-shared:slots-65536,owned-bytes-268435456,metadata-bytes-67108864,work-16777216;external-checked-entry:scalar-only",
        compilation_storage_limits(m, p),
        execution.max_steps,
        execution.max_call_depth,
        execution.max_control_frames,
        execution.max_output_bytes,
        execution.max_stack_values,
        execution.max_heap_bytes,
    )
}

/// Semantic storage authority is internal and can only be derived from the
/// captured CheckedPackage's verified KIR and sealed canonical type context.
#[derive(Clone, Debug, PartialEq, Eq)]
enum StorageContract {
    OwningWasm {
        type_graph: String,
    },
    PartialRecords {
        layout_sha256: String,
    },
    TextBytes {
        layout_sha256: String,
        kir_sha256: String,
        exports_sha256: String,
        limits: String,
    },
    ReturnedLoans {
        layout_sha256: String,
        kir_sha256: String,
        exports_sha256: String,
        relationships_sha256: String,
        limits: String,
    },
    Shared {
        semantic: Vec<u8>,
        sha256: String,
        physical_sha256: String,
    },
}
impl StorageContract {
    fn is_partial(&self) -> bool {
        matches!(self, Self::PartialRecords { .. })
    }
    fn append_lock(&self, text: &mut String) -> Result<(), Diagnostic> {
        match self {
            Self::OwningWasm { type_graph } => text.push_str(&format!(
                "ownership-contract\towning-records-v1\nowning-type-graph\t{type_graph}\n"
            )),
            Self::PartialRecords { layout_sha256 } => text.push_str(&format!(
                "storage-contract\tpartial-records-v1\npartial-type-layout\t{layout_sha256}\n"
            )),
            Self::TextBytes {
                layout_sha256,
                kir_sha256,
                exports_sha256,
                limits,
            } => text.push_str(&format!("storage-contract\ttext-bytes-records-v2\nstorage-type-layout\t{layout_sha256}\nstorage-kir-sha256\t{kir_sha256}\nstorage-export-surface\t{exports_sha256}\nstorage-limits\t{limits}\nstorage-runtime\treference-text-bytes-0,octets-native-0,text-bytes-wasm-0\n")),
            Self::ReturnedLoans {
                layout_sha256,
                kir_sha256,
                exports_sha256,
                relationships_sha256,
                limits,
            } => text.push_str(&format!("storage-contract\treturned-loans-records-v1\nstorage-type-layout\t{layout_sha256}\nstorage-kir-sha256\t{kir_sha256}\nstorage-export-surface\t{exports_sha256}\nreturned-relationships-sha256\t{relationships_sha256}\nstorage-limits\t{limits}\nstorage-runtime\treference-returned-loans-0,returned-loans-native-v2,returned-loans-wasm-v2,returned-loans-mlir-v2\n")),
            Self::Shared {
                semantic, sha256, ..
            } => {
                use std::fmt::Write as _;
                text.push_str(&format!("storage-contract\t{}\nshared-semantic-sha256\t{sha256}\nshared-semantic-bytes\t", shared_identity::CONTRACT));
                for byte in semantic {
                    write!(text, "{byte:02x}")
                        .map_err(|_| error("P200", "shared lock rendering failed"))?;
                }
                text.push('\n');
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct PackageSnapshot {
    anchor: Arc<Anchor>,
    identity: BuildIdentity,
    limits: PackageLimits,
    nodes: BTreeMap<String, Node>,
    files: Vec<InputFile>,
    root: String,
    root_source_id: String,
    legacy: bool,
    language_profile: crate::check::LanguageProfile,
    lock: Vec<u8>,
    cache_key: String,
    storage_contract: Option<StorageContract>,
}
impl PackageSnapshot {
    pub fn files(&self) -> &[InputFile] {
        &self.files
    }
    pub fn root_source_id(&self) -> &str {
        &self.root_source_id
    }
    pub fn is_legacy(&self) -> bool {
        self.legacy
    }
    pub fn target(&self) -> TargetProfile {
        self.identity.target
    }
    pub fn language_profile(&self) -> crate::check::LanguageProfile {
        self.language_profile
    }
    pub(crate) fn shared_wasm_identity(&self) -> &BuildIdentity {
        &self.identity
    }
    pub(crate) fn shared_wasm_physical_sha256(&self) -> Option<&str> {
        match &self.storage_contract {
            Some(StorageContract::Shared {
                physical_sha256, ..
            }) => Some(physical_sha256),
            _ => None,
        }
    }
    /// Authenticate the original checked package against this capture before
    /// exposing its prepared source contract. Filesystem freshness is separate.
    pub(crate) fn shared_wasm_source_contract_sha256<'a>(
        &'a self,
        package: &CheckedPackage,
    ) -> Result<&'a str, Diagnostic> {
        let invalid = || {
            error(
                "P104",
                "shared Wasm source contract requires its exact prepared captured package",
            )
        };
        if !self.language_profile.is_shared()
            || !self.identity.target.is_shared_wasm()
            || package.program().profile() != self.language_profile
            || package.root() != self.root_source_id
        {
            return Err(invalid());
        }
        let Some(StorageContract::Shared { sha256, .. }) = &self.storage_contract else {
            return Err(invalid());
        };
        let witness = package.program().source_witness().ok_or_else(invalid)?;
        if witness.root_id() != Some(self.root_source_id.as_str()) {
            return Err(invalid());
        }
        let source_count: usize = self
            .nodes
            .values()
            .map(|node| node.manifest.sources.len())
            .sum();
        if witness.raw_sources().count() != source_count || package.sources().len() != source_count
        {
            return Err(invalid());
        }
        // Keep the dense diagnostic inventory bound to the same original units.
        for (unit, origin) in witness.raw_sources().zip(package.sources()) {
            if unit.source_id() != Some(origin.id.as_str())
                || unit.source_name() != Some(origin.name.as_str())
                || unit.text() != origin.text
                || unit.virtual_span() != origin.virtual_span
            {
                return Err(invalid());
            }
        }
        for node in self.nodes.values() {
            let routes = self.module_routes(node);
            for (name, path) in &node.manifest.sources {
                let id = join(&node.relative, path);
                let unit = witness
                    .raw_sources()
                    .find(|unit| unit.source_id() == Some(id.as_str()))
                    .ok_or_else(invalid)?;
                let captured = self
                    .files
                    .iter()
                    .find(|file| file.kind == InputKind::Source && file.relative == id)
                    .ok_or_else(invalid)?;
                if unit.source_name() != Some(name.as_str())
                    || unit.text() != captured.text()
                    || unit.routes().len() != routes.len()
                    || unit
                        .routes()
                        .iter()
                        .any(|(route, destination)| routes.get(route) != Some(destination))
                {
                    return Err(invalid());
                }
            }
        }
        Ok(sha256)
    }
    /// The prepared Data artifact authority. Resolution supplies only the old
    /// baseline contract; partial storage cannot compile until preparation.
    pub fn artifact_abi(&self) -> Option<&'static str> {
        if self.language_profile.is_shared() {
            return matches!(self.storage_contract, Some(StorageContract::Shared { .. }))
                .then(|| self.data_artifact_abi(self.storage_contract.as_ref()));
        }
        if self.language_profile.is_returned_loans()
            && !matches!(
                self.storage_contract,
                Some(StorageContract::ReturnedLoans { .. })
            )
        {
            return None;
        }
        if !self.language_profile.is_returned_loans()
            && self.language_profile.is_text_bytes()
            && !matches!(
                self.storage_contract,
                Some(StorageContract::TextBytes { .. })
            )
        {
            return None;
        }
        (self.language_profile.is_data())
            .then(|| self.data_artifact_abi(self.storage_contract.as_ref()))
    }
    fn data_artifact_abi(&self, storage: Option<&StorageContract>) -> &'static str {
        let target = self.identity.target;
        if self.language_profile.is_shared() {
            target.shared_artifact_abi()
        } else if self.language_profile.is_returned_loans() {
            target.returned_loan_artifact_abi()
        } else if self.language_profile.is_text_bytes() {
            target.text_artifact_abi()
        } else {
            target.record_artifact_abi(storage)
        }
    }
    pub fn lock_bytes(&self) -> &[u8] {
        &self.lock
    }
    /// Macro-derived modules whose source, generator/compiler identity, declared
    /// inputs and grants this snapshot binds, in package then module order.
    pub fn derived_modules(&self) -> impl Iterator<Item = &DerivedModule> {
        self.nodes.values().flat_map(|node| node.derived.values())
    }
    /// The captured bytes of a derived module's bundle, for independent
    /// rederivation by a caller that holds the reviewed worker identity.
    pub fn derived_evidence(
        &self,
        module: &DerivedModule,
    ) -> Result<DerivedEvidence<'_>, Diagnostic> {
        let bytes = |path: &str| {
            self.files
                .iter()
                .find(|file| file.relative == path)
                .map(InputFile::bytes)
                .ok_or_else(|| {
                    error(
                        "P207",
                        "derived module evidence is not part of this snapshot",
                    )
                })
        };
        Ok(DerivedEvidence {
            expanded: bytes(&module.source_path)?,
            request: bytes(&module.request_path)?,
            manifest: bytes(&module.manifest_path)?,
            span_map: bytes(&module.span_map_path)?,
        })
    }
    pub fn cache_key(&self) -> &str {
        &self.cache_key
    }
    fn module_routes(&self, node: &Node) -> BTreeMap<String, String> {
        let mut routes = BTreeMap::new();
        if !self.legacy {
            for (name, path) in &node.manifest.sources {
                routes.insert(name.clone(), join(&node.relative, path));
            }
            for (alias, dependency) in &node.manifest.dependencies {
                for (name, path) in &self.nodes[dependency].manifest.sources {
                    routes.insert(format!("{alias}.{name}"), join(dependency, path));
                }
            }
        }
        routes
    }
    pub fn module_sources(&self) -> Vec<ModuleSource> {
        let mut sources = Vec::new();
        for node in self.nodes.values() {
            let routes = self.module_routes(node);
            for (name, path) in &node.manifest.sources {
                let id = join(&node.relative, path);
                let file = self
                    .files
                    .iter()
                    .find(|file| file.relative == id)
                    .expect("sealed source inventory");
                sources.push(ModuleSource {
                    id,
                    name: name.clone(),
                    text: file.text().to_owned(),
                    imports: routes.clone(),
                });
            }
        }
        sources
    }
    fn compile_captured(&self, limits: &ModuleLimits) -> Result<CheckedPackage, ModuleDiagnostic> {
        if limits.language_profile != self.language_profile {
            return Err(ModuleDiagnostic {
                source_id: Some(self.root_source_id.clone()),
                diagnostic: error(
                    "P104",
                    "requested language profile differs from the anchored package manifest",
                ),
            });
        }
        if self.legacy {
            let source = self
                .files
                .iter()
                .find(|file| file.relative == self.root_source_id)
                .expect("sealed legacy source");
            // V1 cannot acquire module visibility while CLI callers retain the
            // legacy export policy. Use the actual old front door, not a second
            // approximation of its lexical or declaration grammar.
            crate::compile_with_limits(source.text(), &limits.frontend).map_err(|diagnostic| {
                ModuleDiagnostic {
                    source_id: Some(self.root_source_id.clone()),
                    diagnostic,
                }
            })?;
        }
        let mut limits = limits.clone();
        limits.allow_legacy_root = self.legacy;
        let checked =
            modules::compile_package(&self.root_source_id, &self.module_sources(), &limits)?;
        Ok(checked)
    }
    /// Compile the captured graph once under the caller's exact limits, then
    /// atomically bind its derived semantic storage contract. Resolution remains
    /// filesystem-only; it does not check source or silently substitute limits.
    /// This checks captured bytes, not filesystem freshness: callers must use
    /// verify_unchanged before materializing or executing an anchored package.
    pub fn prepare_contract(
        &mut self,
        limits: &ModuleLimits,
    ) -> Result<CheckedPackage, ModuleDiagnostic> {
        let checked = self.compile_captured(limits)?;
        self.bind_contract(checked, limits)
    }
    /// Preserve source-capture locks for invalid source so diagnostic tooling
    /// can still analyze it. A successfully checked owning or partial graph may never
    /// fall back to Copy when contract rendering or allocation fails.
    pub fn prepare_lock_contract(&mut self, limits: &ModuleLimits) -> Result<(), ModuleDiagnostic> {
        // A mismatched profile is an authority error, not invalid source.
        if limits.language_profile != self.language_profile {
            return self.compile_captured(limits).map(|_| ());
        }
        match self.compile_captured(limits) {
            Err(failure) if self.language_profile.is_shared() => Err(failure),
            Ok(checked) => self.bind_contract(checked, limits).map(|_| ()),
            // Resource-limit failures are not invalid-source capture authority.
            Err(failure)
                if (self.language_profile.is_text_bytes()
                    || self.language_profile.is_returned_loans())
                    && failure.diagnostic.code == "E0300"
                    && ["O300 in ", "O300 at block ", "K900:"]
                        .iter()
                        .any(|prefix| failure.diagnostic.message.starts_with(prefix)) =>
            {
                // resources.rs fixes these internal code prefixes before any
                // source function name. Source text cannot select the prefix;
                // ordinary O100/O200 diagnostics retain invalid-source capture.
                Err(failure)
            }
            Err(failure)
                if matches!(
                    failure.diagnostic.code,
                    "E0001"
                        | "E0003"
                        | "E0101"
                        | "E0104"
                        | "E0200"
                        | "I900"
                        | "M900"
                        | "G900"
                        | "K900"
                        | "T900"
                        | "DT900"
                        | "EF900"
                        | "O300"
                        | "R900"
                        | "TX900"
                        | "P200"
                        | "P104"
                ) =>
            {
                Err(failure)
            }
            Err(_) => Ok(()),
        }
    }
    fn bind_contract(
        &mut self,
        checked: CheckedPackage,
        limits: &ModuleLimits,
    ) -> Result<CheckedPackage, ModuleDiagnostic> {
        let storage_contract = self.derive_storage_contract(&checked, limits)?;
        if (self.language_profile.is_text_bytes()
            || self.language_profile.is_returned_loans()
            || self.language_profile.is_shared())
            && self.storage_contract.is_some()
            && self.storage_contract != storage_contract
        {
            return Err(ModuleDiagnostic {
                source_id: Some(self.root_source_id.clone()),
                diagnostic: error(
                    "P104",
                    if self.language_profile.is_shared() {
                        "prepared shared storage authority cannot drift under new semantic limits"
                    } else if self.language_profile.is_returned_loans() {
                        "prepared returned-loan storage authority cannot drift under new semantic limits"
                    } else {
                        "prepared Text/Bytes storage authority cannot drift under new semantic limits"
                    },
                ),
            });
        }
        let (lock, cache_key) =
            self.render_lock(storage_contract.as_ref())
                .map_err(|diagnostic| ModuleDiagnostic {
                    source_id: Some(self.root_source_id.clone()),
                    diagnostic,
                })?;
        self.lock = lock;
        self.cache_key = cache_key;
        self.storage_contract = storage_contract;
        Ok(checked)
    }
    pub fn compile(&self, limits: &ModuleLimits) -> Result<CheckedPackage, ModuleDiagnostic> {
        let checked = self.compile_captured(limits)?;
        if self.derive_storage_contract(&checked, limits)? != self.storage_contract {
            return Err(ModuleDiagnostic {
                source_id: Some(self.root_source_id.clone()),
                diagnostic: error(
                    "P104",
                    "owning or partial package storage contract requires semantic preparation under the requested compiler limits",
                ),
            });
        }
        Ok(checked)
    }
    fn derive_storage_contract(
        &self,
        checked: &CheckedPackage,
        limits: &ModuleLimits,
    ) -> Result<Option<StorageContract>, ModuleDiagnostic> {
        crate::native::reject_cpu_checked(checked.program()).map_err(|diagnostic| {
            ModuleDiagnostic {
                source_id: Some(self.root_source_id.clone()),
                diagnostic: error("P104", diagnostic.message),
            }
        })?;
        if self.language_profile.is_shared() {
            return self
                .derive_shared_storage_contract(checked, limits)
                .map(Some);
        }
        if self.identity.target.is_shared_wasm() {
            return Err(ModuleDiagnostic {
                source_id: Some(self.root_source_id.clone()),
                diagnostic: error(
                    "P104",
                    "shared Wasm package target requires the shared-ownership-experiment-0 language profile",
                ),
            });
        }
        if self.identity.target == TargetProfile::CheckedJit {
            return Err(ModuleDiagnostic {
                source_id: Some(self.root_source_id.clone()),
                diagnostic: error(
                    "P104",
                    "checked-JIT package target requires its exact shared source contract",
                ),
            });
        }
        if checked.program().type_context().has_shared_descriptors() {
            return Err(ModuleDiagnostic {
                source_id: Some(self.root_source_id.clone()),
                diagnostic: error(
                    "P104",
                    "shared descriptors have no package storage contract, including unused entries",
                ),
            });
        }
        if self.language_profile.is_returned_loans() {
            return self
                .derive_returned_loan_storage_contract(checked, limits)
                .map(Some);
        }
        if !self.language_profile.is_data() {
            return Ok(None);
        }
        if self.language_profile.is_text_bytes() {
            return self.derive_text_storage_contract(checked, limits).map(Some);
        }
        self.derive_record_storage_contract(checked)
    }
    fn derive_shared_storage_contract(
        &self,
        checked: &CheckedPackage,
        limits: &ModuleLimits,
    ) -> Result<StorageContract, ModuleDiagnostic> {
        let fail = |diagnostic| ModuleDiagnostic {
            source_id: Some(self.root_source_id.clone()),
            diagnostic,
        };
        if self.identity.target == TargetProfile::Wasm {
            return Err(fail(error(
                "P104",
                "source sharing package grants no serialized Wasm authority",
            )));
        }
        let physical = match self.identity.target {
            TargetProfile::Reference => shared_identity::REFERENCE_ABI.as_bytes().to_vec(),
            TargetProfile::NativeLlvm | TargetProfile::NativeMlir | TargetProfile::CheckedJit => {
                crate::native::shared_source_contract(checked.program()).map_err(fail)?
            }
            TargetProfile::WasmSharedLocal | TargetProfile::WasmSharedAtomic => {
                crate::wasm_shared::package_physical_contract(checked, limits, &self.identity)
                    .map_err(fail)?
            }
            TargetProfile::Wasm => unreachable!(),
        };
        let limits = shared_storage_limits(limits, &self.limits);
        let semantic = shared_identity::derive(
            checked,
            &limits,
            &self.identity,
            &physical,
            self.limits.max_lock_bytes / 2,
        )
        .map_err(fail)?;
        let sha256 = sha256_hex(&semantic);
        let physical_sha256 = sha256_hex(&physical);
        Ok(StorageContract::Shared {
            semantic,
            sha256,
            physical_sha256,
        })
    }
    fn derive_returned_loan_storage_contract(
        &self,
        checked: &CheckedPackage,
        limits: &ModuleLimits,
    ) -> Result<StorageContract, ModuleDiagnostic> {
        let fail = |diagnostic| ModuleDiagnostic {
            source_id: Some(self.root_source_id.clone()),
            diagnostic,
        };
        let context = checked.program().type_context();
        // Rebuild storage and relationship descriptors from captured source.
        // No arbitrary object/interface digest supplies authority.
        let descriptor = crate::partial_abi::Descriptor::build_octets_v2(context).map_err(|e| {
            fail(error(
                "P104",
                format!("returned-loan storage preparation: {e:?}"),
            ))
        })?;
        let layout_sha256 = descriptor
            .digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let program = checked.program().typed_ir.program();
        use std::fmt::Write as _;
        let relationships = crate::returned_loan_identity::program_digest(
            &checked.program().typed_ir,
            self.limits.max_lock_bytes,
        )
        .map_err(|e| {
            fail(error(
                if matches!(
                    e,
                    crate::returned_loan_identity::ContractError::Budget
                        | crate::returned_loan_identity::ContractError::Allocation
                ) {
                    "P200"
                } else {
                    "P104"
                },
                format!("returned relationship preparation: {e:?}"),
            ))
        })?;
        let mut kir = ContractDigest::new(
            b"khan-returned-loans-package-sealed-kir\0v1\0",
            self.limits.max_lock_bytes,
        );
        write!(&mut kir, "{program:?}")
            .map_err(|_| fail(error("P200", "returned sealed KIR byte budget exhausted")))?;
        let mut exports = ContractDigest::new(
            b"khan-returned-loans-package-root-export-surface\0v1\0",
            self.limits.max_lock_bytes,
        );
        for symbol in checked.symbols().iter().filter(|s| {
            s.source_id == checked.root() && !s.foreign && (s.public || s.name == "main")
        }) {
            if let Some(signature) = checked.program().signatures().get(&symbol.internal_name) {
                writeln!(
                    &mut exports,
                    "{:?} {:?} {:?}",
                    symbol.name, symbol.internal_name, signature
                )
                .map_err(|_| {
                    fail(error(
                        "P200",
                        "returned export contract byte budget exhausted",
                    ))
                })?;
            }
        }
        Ok(StorageContract::ReturnedLoans {
            layout_sha256,
            kir_sha256: kir.finish(),
            exports_sha256: exports.finish(),
            relationships_sha256: relationships.iter().map(|b| format!("{b:02x}")).collect(),
            limits: format!(
                "{};returned-runtime:views-1024,view-work-8388608,path-parent-depth-256,handoff-cells-262144;record-storage:roots-4096,snapshot-cache-16777216,geometry-1048576,descriptor-rows-4096,descriptor-edges-65536,descriptor-depth-256,ownership-work-8388608,call-ownership-work-1048576,shared-payload-heap-16777216;native-execution:frame-bytes-8192,record-sync-scratch-4096,frames-256,instructions-1048576",
                text_storage_limits(limits, &self.limits)
            ),
        })
    }
    fn derive_text_storage_contract(
        &self,
        checked: &CheckedPackage,
        limits: &ModuleLimits,
    ) -> Result<StorageContract, ModuleDiagnostic> {
        let fail = |diagnostic| ModuleDiagnostic {
            source_id: Some(self.root_source_id.clone()),
            diagnostic,
        };
        if self.identity.target == TargetProfile::NativeMlir {
            return Err(fail(error(
                "P104",
                "Text/Bytes package contract grants no MLIR authority",
            )));
        }
        let descriptor =
            crate::partial_abi::Descriptor::build_octets_v2(checked.program().type_context())
                .map_err(|e| fail(error("P104", format!("typed storage preparation: {e:?}"))))?;
        let layout_sha256 = descriptor
            .digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        use std::fmt::Write as _;
        let mut kir = ContractDigest::new(
            b"khan-text-package-sealed-kir-v1\0",
            self.limits.max_lock_bytes,
        );
        write!(&mut kir, "{:?}", checked.program().typed_ir.program())
            .map_err(|_| fail(error("P200", "sealed KIR contract byte budget exhausted")))?;
        let mut exports = ContractDigest::new(
            b"khan-text-package-root-export-surface-v1\0",
            self.limits.max_lock_bytes,
        );
        for symbol in checked.symbols().iter().filter(|s| {
            s.source_id == checked.root() && !s.foreign && (s.public || s.name == "main")
        }) {
            if let Some(signature) = checked.program().signatures().get(&symbol.internal_name) {
                writeln!(
                    &mut exports,
                    "{:?} {:?} {:?}",
                    symbol.name, symbol.internal_name, signature
                )
                .map_err(|_| fail(error("P200", "export contract byte budget exhausted")))?;
            }
        }
        Ok(StorageContract::TextBytes {
            layout_sha256,
            kir_sha256: kir.finish(),
            exports_sha256: exports.finish(),
            limits: text_storage_limits(limits, &self.limits),
        })
    }
    fn derive_record_storage_contract(
        &self,
        checked: &CheckedPackage,
    ) -> Result<Option<StorageContract>, ModuleDiagnostic> {
        if checked.program().program().types.types.iter().any(|d| {
            matches!(
                d,
                crate::type_context::TypeDefinition::OwnedText
                    | crate::type_context::TypeDefinition::OwnedBytes
            )
        }) {
            return Err(ModuleDiagnostic {
                source_id: Some(self.root_source_id.clone()),
                diagnostic: error(
                    "P104",
                    "text/bytes require a separately versioned package storage contract",
                ),
            });
        }
        if checked
            .program()
            .typed_ir
            .program()
            .functions
            .iter()
            .flat_map(|function| &function.blocks)
            .flat_map(|block| &block.instructions)
            .any(|instruction| {
                matches!(
                    instruction.kind,
                    crate::kir::InstructionKind::OwnerFieldTake { .. }
                        | crate::kir::InstructionKind::OwnerFieldInit { .. }
                        | crate::kir::InstructionKind::OwnerFieldReplace { .. }
                )
            })
        {
            // Descriptor construction validates all sealed ground declarations,
            // generated instances, ownership shapes and physical layout bounds.
            // Its digest includes canonical types and the frozen wire semantics;
            // neither a caller flag nor a supplied digest can choose this branch.
            let descriptor = crate::partial_abi::Descriptor::build(
                checked.program().type_context(),
            )
            .map_err(|e| ModuleDiagnostic {
                source_id: Some(self.root_source_id.clone()),
                diagnostic: error(
                    "P104",
                    format!("partial storage contract preparation: {e:?}"),
                ),
            })?;
            let layout_sha256 = descriptor
                .digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            return Ok(Some(StorageContract::PartialRecords { layout_sha256 }));
        }
        self.derive_owning_wasm_storage_contract(checked)
    }
    fn derive_owning_wasm_storage_contract(
        &self,
        checked: &CheckedPackage,
    ) -> Result<Option<StorageContract>, ModuleDiagnostic> {
        // Preserve the original whole-owner contract and every older target byte.
        if self.identity.target != TargetProfile::Wasm {
            return Ok(None);
        }
        let context = checked.program().type_context();
        let fail = |message: String| ModuleDiagnostic {
            source_id: Some(self.root_source_id.clone()),
            diagnostic: error("P104", message),
        };
        let mut owning = false;
        for index in 0..context.len() {
            let ty = context
                .ground_type(index)
                .map_err(|e| fail(e.to_string()))?;
            if matches!(
                context.definition_of(ty).map_err(|e| fail(e.to_string()))?,
                crate::type_context::TypeDefinition::Record { .. }
            ) && !context
                .capabilities_of(ty)
                .map_err(|e| fail(e.to_string()))?
                .copy
            {
                context
                    .ownership_shape(ty, Default::default())
                    .map_err(|e| fail(e.to_string()))?;
                owning = true;
            }
        }
        if !owning {
            return Ok(None);
        }
        // Final descriptors include generated instances and unused ground
        // declarations. Sorted canonical hashes bind their exact structure;
        // the captured source graph separately binds visibility and headers.
        const DOMAIN: &[u8] = b"khan-owning-package-type-graph\0v1\0";
        let bytes = context
            .len()
            .checked_mul(32)
            .and_then(|n| n.checked_add(DOMAIN.len() + 8))
            .filter(|n| *n <= self.limits.max_lock_bytes)
            .ok_or_else(|| ModuleDiagnostic {
                source_id: Some(self.root_source_id.clone()),
                diagnostic: error("P200", "owning type contract byte budget exhausted"),
            })?;
        let mut hashes = Vec::new();
        hashes
            .try_reserve_exact(context.len())
            .map_err(|_| fail("owning type contract allocation exhausted".into()))?;
        for index in 0..context.len() {
            hashes.push(
                context
                    .canonical_hash(&context.type_id(index).expect("validated type index"))
                    .map_err(|e| fail(e.to_string()))?,
            );
        }
        hashes.sort_unstable();
        let mut framed = Vec::new();
        framed
            .try_reserve_exact(bytes)
            .map_err(|_| fail("owning type contract allocation exhausted".into()))?;
        framed.extend_from_slice(DOMAIN);
        framed.extend_from_slice(&(hashes.len() as u64).to_le_bytes());
        for hash in hashes {
            framed.extend_from_slice(&hash);
        }
        Ok(Some(StorageContract::OwningWasm {
            type_graph: sha256_hex(&framed),
        }))
    }
    pub fn validate_lock_bytes(&self, bytes: &[u8]) -> Result<(), Diagnostic> {
        if bytes.len() > self.limits.max_lock_bytes {
            return Err(error("P200", "lock byte budget exhausted"));
        }
        if bytes != self.lock {
            return Err(error(
                "P205",
                "lock differs from exact source graph/compiler/target contract",
            ));
        }
        Ok(())
    }
    pub fn load_lock(&mut self, path: &Path) -> Result<(), Diagnostic> {
        self.verify_unchanged()?;
        let relative = self.anchor.relative(path)?;
        let remaining = self
            .limits
            .max_total_bytes
            .saturating_sub(self.files.iter().map(|f| f.bytes().len()).sum());
        let lock = self.anchor.read(
            &relative,
            InputKind::Lock,
            self.limits.max_lock_bytes.min(remaining),
        )?;
        if self
            .files
            .iter()
            .any(|file| file.id == lock.id || file.relative == relative)
        {
            return Err(error("P203", "lock file aliases an existing input"));
        }
        self.validate_lock_bytes(lock.bytes())?;
        self.files.push(lock);
        self.files.sort_by(|a, b| a.relative.cmp(&b.relative));
        self.verify_unchanged()
    }
    pub fn verify_unchanged(&self) -> Result<(), Diagnostic> {
        self.anchor.verify()?;
        for file in &self.files {
            let current = self
                .anchor
                .read(&file.relative, file.kind, file.bytes().len())?;
            if current.id != file.id || current.bytes() != file.bytes() {
                return Err(error(
                    "P202",
                    "package input identity/content changed after snapshot",
                ));
            }
        }
        self.scan_sources()
    }
    pub fn protect_output(&self, output: &Path) -> Result<(), Diagnostic> {
        if !output.is_absolute() {
            return Err(error("P206", "output must be explicit and absolute"));
        }
        let parent = output
            .parent()
            .ok_or_else(|| error("P206", "missing output parent"))?;
        let anchor = Anchor::open(parent)?;
        let name = output
            .file_name()
            .ok_or_else(|| error("P206", "missing output filename"))?;
        let location = descriptor_path(&anchor.directory).join(name);
        match fs::symlink_metadata(&location) {
            Ok(meta) => {
                if !meta.is_file() || self.files.iter().any(|file| file.id == file_id(&meta)) {
                    return Err(error(
                        "P206",
                        "output aliases a protected input or is not a regular file",
                    ));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_error("output metadata", e)),
        }
        if self.files.iter().any(|file| file.path == output) {
            return Err(error("P206", "output is a protected source/manifest/lock"));
        }
        Ok(())
    }
    pub fn write_new(&self, output: &Path, bytes: &[u8]) -> Result<(), Diagnostic> {
        self.write_new_with_mode(output, bytes, false)
    }
    pub fn write_new_executable(&self, output: &Path, bytes: &[u8]) -> Result<(), Diagnostic> {
        self.write_new_with_mode(output, bytes, true)
    }
    fn write_new_with_mode(
        &self,
        output: &Path,
        bytes: &[u8],
        executable: bool,
    ) -> Result<(), Diagnostic> {
        if bytes.len() > self.limits.max_output_bytes {
            return Err(error("P200", "output byte budget exhausted"));
        }
        self.verify_unchanged()?;
        self.protect_output(output)?;
        let parent = Anchor::open(
            output
                .parent()
                .ok_or_else(|| error("P206", "missing output parent"))?,
        )?;
        let name = output
            .file_name()
            .ok_or_else(|| error("P206", "missing output filename"))?;
        // Staging has no pathname that another writer can substitute or that
        // cleanup could accidentally unlink after losing ownership.
        let mut file = anonymous_output(&parent.directory, executable)?;
        file.write_all(bytes)
            .map_err(|e| io_error("write unnamed artifact", e))?;
        file.sync_all()
            .map_err(|e| io_error("sync unnamed artifact", e))?;
        self.verify_unchanged()?;
        self.protect_output(output)?;
        parent.verify()?;
        install_descriptor(&file, &parent.directory, name)?;
        // A package graph and a filesystem namespace are not one transaction.
        // After the link exists, any failed recheck is explicit. Never unlink a
        // name that a concurrent caller may have replaced with a borrowed file.
        let postcheck = (|| {
            parent
                .directory
                .sync_all()
                .map_err(|e| io_error("sync output directory", e))?;
            parent.verify()?;
            let installed = open_child(&parent.directory, name, false, false)?;
            if file_id(
                &installed
                    .metadata()
                    .map_err(|e| io_error("installed identity", e))?,
            ) != file_id(&file.metadata().map_err(|e| io_error("owned identity", e))?)
            {
                return Err(error("P206", "installed output was replaced"));
            }
            self.verify_unchanged()
        })();
        postcheck.map_err(|diagnostic: Diagnostic| error("P206", format!("post-install check failed; destination retained for inspection and not admitted: {diagnostic}")))
    }
    pub fn v2_manifest_proposal(&self) -> Result<String, Diagnostic> {
        if !self.legacy {
            return Err(error("P201", "migration proposal requires standalone v1"));
        }
        let node = &self.nodes[&self.root];
        Ok(format!(
            "# Proposed only: source needs an explicit `module main;` declaration.\nschema_version = 2\nname = \"{}\"\nversion = \"{}\"\nentry = \"main\"\npublish = false\n[sources]\nmain = \"{}\"\n",
            node.manifest.name, node.manifest.version, node.manifest.sources["main"]
        ))
    }
    fn scan_sources(&self) -> Result<(), Diagnostic> {
        let declared: BTreeSet<_> = self
            .files
            .iter()
            .filter(|f| f.kind == InputKind::Source)
            .map(|f| f.relative.clone())
            .collect();
        let mut roots = BTreeSet::new();
        for node in self.nodes.values() {
            for source in node.manifest.sources.values() {
                let path = Path::new(source);
                let root = if path.parent().is_none_or(|p| p.as_os_str().is_empty()) {
                    node.relative.clone()
                } else {
                    join(
                        &node.relative,
                        path.components()
                            .next()
                            .and_then(|c| c.as_os_str().to_str())
                            .expect("validated path"),
                    )
                };
                roots.insert(root);
            }
        }
        let roots: Vec<_> = roots
            .iter()
            .filter(|path| {
                !roots.iter().any(|other| {
                    other != *path && (other.is_empty() || Path::new(path).starts_with(other))
                })
            })
            .cloned()
            .collect();
        let mut queue: Vec<_> = roots.into_iter().map(|path| (path, 1usize)).collect();
        let mut entries = 0usize;
        let mut seen = BTreeSet::new();
        let mut source_seen = BTreeSet::new();
        while let Some((relative, depth)) = queue.pop() {
            if depth > self.limits.max_directory_depth {
                return Err(error("P200", "source directory depth budget exhausted"));
            }
            let directory = self.anchor.directory(&relative)?;
            if !seen.insert(file_id(
                &directory
                    .metadata()
                    .map_err(|e| io_error("directory identity", e))?,
            )) {
                return Err(error("P203", "source directories alias/cycle"));
            }
            let listing = fs::read_dir(descriptor_path(&directory))
                .map_err(|e| io_error("source directory scan", e))?;
            let mut children = Vec::new();
            for entry in listing {
                entries += 1;
                if entries > self.limits.max_directory_entries {
                    return Err(error("P200", "source directory entry budget exhausted"));
                }
                children.push(entry.map_err(|e| io_error("source directory entry", e))?);
            }
            children.sort_by_key(|entry| entry.file_name());
            for child in children {
                let name = child.file_name();
                let name = name
                    .to_str()
                    .ok_or_else(|| error("P202", "source tree filenames must be UTF-8"))?;
                let path = join(&relative, name);
                let kind = child
                    .file_type()
                    .map_err(|e| io_error("source tree file type", e))?;
                if kind.is_symlink() || (!kind.is_dir() && !kind.is_file()) {
                    return Err(error(
                        "P202",
                        "source tree contains a symlink or special file",
                    ));
                }
                if kind.is_dir() {
                    queue.push((path, depth + 1));
                } else if name.ends_with(".kh") || name.ends_with(".khan") {
                    if !declared.contains(&path) {
                        return Err(error(
                            "P203",
                            format!("undeclared source in package source tree: {path}"),
                        ));
                    }
                    source_seen.insert(path);
                }
            }
        }
        if source_seen != declared {
            return Err(error(
                "P202",
                "declared source disappeared during inventory scan",
            ));
        }
        Ok(())
    }
    fn append_data_lock_contract(
        &self,
        text: &mut String,
        storage: Option<&StorageContract>,
    ) -> Result<(), Diagnostic> {
        let abi = self.data_artifact_abi(storage);
        let (contract, capture_only) = if self.language_profile.is_shared() {
            (
                "data-module-contract\tshared-source-modules-v1\ntype-contract\tfinite-recursive-shared-descriptors-v1\nrelationship-contract\tjoint-source-owner-borrow-lifetimes-v1\n",
                storage.is_none(),
            )
        } else if self.language_profile.is_returned_loans() {
            (
                "data-module-contract\treturned-loan-data-modules-1\ntype-contract\tground-returned-loans-v1\nrelationship-contract\tkhan-returned-loans-v2\n",
                storage.is_none(),
            )
        } else if self.language_profile.is_text_bytes() {
            (
                "data-module-contract\ttext-data-modules-1\ntype-contract\tground-text-bytes-v2\n",
                storage.is_none(),
            )
        } else {
            (
                "data-module-contract\tdata-modules-1\ntype-contract\tground-types-v1\n",
                false,
            )
        };
        text.push_str(contract);
        if capture_only {
            text.push_str("storage-contract\tcapture-only\n");
        } else {
            text.push_str(&format!("artifact-abi\t{abi}\n"));
        }
        if let Some(storage) = storage {
            storage.append_lock(text)?;
        }
        Ok(())
    }
    fn render_lock(
        &self,
        storage: Option<&StorageContract>,
    ) -> Result<(Vec<u8>, String), Diagnostic> {
        let profile_bound = self
            .nodes
            .values()
            .any(|node| node.manifest.schema_version >= 3);
        let data = self.language_profile.is_data();
        let mut text = format!(
            "{}\nprofile\tprivate-local-package-0\ncompiler\t{}\ntarget\t{}\nroot\t{}\n",
            if self.language_profile.is_shared() {
                "khan-lock-v8"
            } else if self.language_profile.is_returned_loans() {
                "khan-lock-v7"
            } else if self.language_profile.is_text_bytes() {
                "khan-lock-v6"
            } else if storage.is_some_and(StorageContract::is_partial) {
                "khan-lock-v5"
            } else if data {
                "khan-lock-v4"
            } else if profile_bound {
                "khan-lock-v3"
            } else {
                "khan-lock-v1"
            },
            self.identity.compiler_sha256,
            self.identity.target.name(),
            shown(&self.root)
        );
        if profile_bound {
            text.push_str(&format!(
                "language-profile\t{}\n",
                language_profile_name(self.language_profile)
            ));
        }
        if data || self.language_profile.is_returned_loans() || self.language_profile.is_shared() {
            self.append_data_lock_contract(&mut text, storage)?;
        }
        for node in self.nodes.values() {
            let manifest = join(&node.relative, "Khan.toml");
            let file = self
                .files
                .iter()
                .find(|f| f.relative == manifest)
                .expect("sealed manifest");
            text.push_str(&format!(
                "package\t{}\t{}\t{}\t{}",
                shown(&node.relative),
                node.manifest.name,
                node.manifest.version,
                file.sha256
            ));
            if profile_bound {
                text.push_str(&format!(
                    "\t{}\t{}",
                    node.manifest.schema_version,
                    language_profile_name(node.manifest.language_profile)
                ));
            }
            text.push('\n');
            for (name, path) in &node.manifest.sources {
                let relative = join(&node.relative, path);
                let file = self
                    .files
                    .iter()
                    .find(|f| f.relative == relative)
                    .expect("sealed source");
                text.push_str(&format!(
                    "source\t{}\t{name}\t{path}\t{}\t{}\n",
                    shown(&node.relative),
                    file.bytes().len(),
                    file.sha256
                ));
            }
            for (alias, path) in &node.manifest.dependencies {
                text.push_str(&format!(
                    "dependency\t{}\t{alias}\t{path}\n",
                    shown(&node.relative)
                ));
            }
            for module in node.derived.values() {
                module.append_lock(&mut text);
            }
        }
        let cache_key = sha256_hex(text.as_bytes());
        text.push_str(&format!("graph\t{cache_key}\n"));
        if text.len() > self.limits.max_lock_bytes {
            return Err(error("P200", "generated lock byte budget exhausted"));
        }
        Ok((text.into_bytes(), cache_key))
    }
}

pub fn resolve(
    workspace_root: &Path,
    package_dir: &Path,
    identity: &BuildIdentity,
    limits: &PackageLimits,
) -> Result<PackageSnapshot, Diagnostic> {
    limits.validate()?;
    let anchor = Arc::new(Anchor::open(workspace_root)?);
    let root = anchor.relative(package_dir)?;
    let mut resolver = Resolver {
        anchor: anchor.clone(),
        limits: limits.clone(),
        nodes: BTreeMap::new(),
        active: BTreeSet::new(),
        roots: BTreeMap::new(),
        files: BTreeMap::new(),
        file_ids: BTreeMap::new(),
        names: BTreeMap::new(),
        total_bytes: 0,
        sources: 0,
        dependencies: 0,
        compiler_sha256: identity.compiler_sha256.clone(),
    };
    resolver.visit(&root, 1)?;
    let legacy = resolver.nodes[&root].manifest.legacy;
    let language_profile = resolver.nodes[&root].manifest.language_profile;
    if identity.target.is_shared_wasm() && !language_profile.is_shared() {
        return Err(error(
            "P104",
            "shared Wasm package target requires the shared-ownership-experiment-0 language profile",
        ));
    }
    if let Some(node) = resolver
        .nodes
        .values()
        .find(|node| node.manifest.language_profile != language_profile)
    {
        return Err(error(
            "P104",
            format!(
                "package {} language profile {} differs from root {}",
                shown(&node.relative),
                language_profile_name(node.manifest.language_profile),
                language_profile_name(language_profile)
            ),
        ));
    }
    if resolver.nodes.values().any(|n| n.manifest.legacy) && !(legacy && resolver.nodes.len() == 1)
    {
        return Err(error(
            "P201",
            "v1 is a standalone profile; dependencies require explicit v2 modules",
        ));
    }
    let root_source_id = join(
        &root,
        &resolver.nodes[&root].manifest.sources[&resolver.nodes[&root].manifest.entry],
    );
    let mut snapshot = PackageSnapshot {
        anchor,
        identity: identity.clone(),
        limits: limits.clone(),
        nodes: resolver.nodes,
        files: resolver.files.into_values().collect(),
        root,
        root_source_id,
        legacy,
        language_profile,
        lock: Vec::new(),
        cache_key: String::new(),
        storage_contract: None,
    };
    snapshot.scan_sources()?;
    let (lock, cache_key) = snapshot.render_lock(None)?;
    snapshot.lock = lock;
    snapshot.cache_key = cache_key;
    snapshot.verify_unchanged()?;
    Ok(snapshot)
}
