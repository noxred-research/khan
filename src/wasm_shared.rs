//! Checked source Wasm packages with the compiled Rust ownership runtime.
//! This private artifact ABI grants neither C nor cross-Worker handle authority.
use crate::check::CheckedProgram;
use crate::digest::sha256_hex;
use crate::modules::{CheckedPackage, ModuleLimits};
use crate::native::{self, SharedWasmTarget};
use crate::package::{BuildIdentity, PackageSnapshot, TargetProfile};
use crate::{Diagnostic, Span};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_MODULE: usize = 8 * 1024 * 1024;
const MAX_MANIFEST: usize = 1024 * 1024;
const STACK_BYTES: usize = 8 * 1024 * 1024;
const LIFECYCLE: [&str; 8] = [
    "khan_wasm_context_new_v1",
    "khan_wasm_context_inputs_v1",
    "khan_wasm_context_outputs_v1",
    "khan_wasm_context_report_v1",
    "khan_wasm_context_finish_v1",
    "khan_wasm_context_drop_v1",
    "khan_wasm_bootstrap_status_v1",
    "khan_wasm_bootstrap_alloc_v1",
];
static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Local,
    Atomic,
}
impl Target {
    fn native(self) -> SharedWasmTarget {
        match self {
            Self::Local => SharedWasmTarget::Local,
            Self::Atomic => SharedWasmTarget::Atomic,
        }
    }
    fn from_profile(profile: TargetProfile) -> Result<Self, Diagnostic> {
        match profile {
            TargetProfile::WasmSharedLocal => Ok(Self::Local),
            TargetProfile::WasmSharedAtomic => Ok(Self::Atomic),
            _ => Err(error(
                "shared Wasm requires an explicit Local or Atomic target",
            )),
        }
    }
    fn mode(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Atomic => "atomic",
        }
    }
    fn pages(self) -> usize {
        match self {
            Self::Local => 512,
            Self::Atomic => 1024,
        }
    }
}

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("B003", message, Span::default())
}
fn limits() -> Value {
    json!({"max_steps":10000000,"max_call_depth":16,"max_resource_bytes":16777216,
        "max_resource_handles":4096,"max_output_bytes":1048576})
}
fn valid_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn run(command: &mut Command) -> Result<String, Diagnostic> {
    let result = command
        .output()
        .map_err(|e| error(format!("shared Wasm tool failed: {e}")))?;
    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(error(format!(
            "shared Wasm tool {}: {}",
            result.status,
            &stderr[..stderr.floor_char_boundary(16384)]
        )));
    }
    String::from_utf8(result.stdout).map_err(|_| error("shared Wasm tool returned non-UTF8 output"))
}
fn file_digest(path: &Path) -> Result<String, Diagnostic> {
    let mut file =
        File::open(path).map_err(|e| error(format!("cannot read {}: {e}", path.display())))?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|e| error(format!("cannot hash {}: {e}", path.display())))?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(crate::digest::hex(digest.finalize().as_ref()))
}
fn executable(name: &str) -> Result<PathBuf, Diagnostic> {
    let candidate = Path::new(name);
    let path = if candidate.components().count() > 1 {
        candidate.to_path_buf()
    } else {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|directory| directory.join(name))
            .find(|candidate| candidate.is_file())
            .ok_or_else(|| error(format!("required installed tool {name} is unavailable")))?
    };
    if !path.is_file() {
        return Err(error(format!(
            "required installed tool {name} is unavailable"
        )));
    }
    // LLD chooses its driver from argv[0]; resolving wasm-ld to lld changes ABI.
    // File::open still follows the leaf symlink when hashing actual tool bytes.
    if path.is_absolute() {
        Ok(path)
    } else {
        std::env::current_dir()
            .map(|root| root.join(path))
            .map_err(|e| error(format!("cannot resolve installed tool {name}: {e}")))
    }
}
#[derive(Debug)]
struct Runtime {
    archive: PathBuf,
    archive_sha256: String,
    fingerprint: String,
    clang: PathBuf,
    clang_sha256: String,
    linker: PathBuf,
    linker_sha256: String,
}
impl Runtime {
    fn verify(&self) -> Result<(), Diagnostic> {
        for (path, expected, name) in [
            (&self.archive, &self.archive_sha256, "runtime archive"),
            (&self.clang, &self.clang_sha256, "Clang"),
            (&self.linker, &self.linker_sha256, "wasm-ld"),
        ] {
            if file_digest(path)? != *expected {
                return Err(error(format!(
                    "shared Wasm {name} changed after preparation"
                )));
            }
        }
        Ok(())
    }
}
/// Locates the Khan source checkout that holds the shared-runtime build tool. The compile-time manifest
/// directory is deliberately not embedded in release binaries: it would make the compiler's bytes depend on
/// the build path (a reproducible-build defect recorded in docs/spec/release-qualification.md). Lookup order:
/// `KHAN_SOURCE_ROOT`, the `CARGO_MANIFEST_DIR` that `cargo run`/`cargo test` set in the process environment (read at
/// run time, never embedded), ancestors of the running executable, ancestors of the current directory.
fn source_root() -> Result<PathBuf, Diagnostic> {
    #[cfg(test)]
    {
        Ok(PathBuf::from(env!("CARGO_MANIFEST_DIR")))
    }
    #[cfg(not(test))]
    {
        let is_root = |dir: &Path| {
            dir.join("Cargo.toml").is_file()
                && dir.join("tools/build_shared_wasm_runtime.py").is_file()
        };
        if let Some(explicit) = std::env::var_os("KHAN_SOURCE_ROOT") {
            let explicit = PathBuf::from(explicit);
            return if is_root(&explicit) {
                Ok(explicit)
            } else {
                Err(error(
                    "KHAN_SOURCE_ROOT does not name a Khan source checkout (Cargo.toml and tools/build_shared_wasm_runtime.py required)",
                ))
            };
        }
        if let Some(cargo) = std::env::var_os("CARGO_MANIFEST_DIR") {
            let cargo = PathBuf::from(cargo);
            if is_root(&cargo) {
                return Ok(cargo);
            }
        }
        let starts = [std::env::current_exe().ok(), std::env::current_dir().ok()];
        for start in starts.into_iter().flatten() {
            for dir in start.ancestors() {
                if is_root(dir) {
                    return Ok(dir.to_path_buf());
                }
            }
        }
        Err(error(
            "cannot locate the Khan source checkout for the shared Wasm runtime build; set KHAN_SOURCE_ROOT",
        ))
    }
}
fn runtime(target: Target, triple: &str, layout: &str) -> Result<Runtime, Diagnostic> {
    let root = source_root()?;
    let directory = root.join("target/shared-wasm-runtime").join(target.mode());
    let builder = root.join("tools/build_shared_wasm_runtime.py");
    run(Command::new("python3")
        .arg(&builder)
        .args(["--mode", target.mode(), "--out"])
        .arg(&directory)
        .args(["--triple", triple, "--data-layout", layout]))?;
    let path = directory.join("runtime.json");
    let bytes = fs::read(&path).map_err(|e| error(format!("cannot read runtime contract: {e}")))?;
    if bytes.len() > 32 * 1024 * 1024 {
        return Err(error("runtime contract budget exhausted"));
    }
    let contract: Value =
        serde_json::from_slice(&bytes).map_err(|_| error("invalid runtime build contract"))?;
    for (key, expected) in [
        ("mode", target.mode()),
        ("triple", triple),
        ("data_layout", layout),
    ] {
        if contract[key].as_str() != Some(expected) {
            return Err(error("runtime target contract mismatch"));
        }
    }
    let archive = PathBuf::from(
        contract["archive"]
            .as_str()
            .ok_or_else(|| error("missing runtime archive"))?,
    );
    if !archive.is_absolute() {
        return Err(error("runtime archive path must be absolute"));
    }
    let archive_sha256 = contract["archive_sha256"]
        .as_str()
        .ok_or_else(|| error("missing runtime archive digest"))?;
    let contract_sha256 = contract["contract_sha256"]
        .as_str()
        .ok_or_else(|| error("missing runtime contract digest"))?;
    if !valid_digest(archive_sha256)
        || !valid_digest(contract_sha256)
        || file_digest(&archive)? != archive_sha256
    {
        return Err(error("runtime archive integrity mismatch"));
    }
    let clang = executable("clang")?;
    let linker_name = run(Command::new(&clang).arg("-print-prog-name=wasm-ld"))?;
    let linker = executable(linker_name.trim())?;
    let clang_sha256 = file_digest(&clang)?;
    let linker_sha256 = file_digest(&linker)?;
    let identity = json!({"domain":"khan-shared-wasm-runtime-v1","mode":target.mode(),
        "triple":triple,"data_layout":layout,"contract_sha256":contract_sha256,
        "archive_sha256":archive_sha256,"clang_sha256":clang_sha256,
        "clang_version":run(Command::new(&clang).arg("--version"))?,
        "linker_sha256":linker_sha256,"linker_version":run(Command::new(&linker).arg("--version"))?,
        "producer_sha256":sha256_hex(include_bytes!("wasm_shared.rs")),
        "link_profile":{"memory_pages":target.pages(),"stack_bytes":STACK_BYTES,"stack_first":true,
            "shared":target==Target::Atomic,"private_table_max":65536,"defined_entry_abi":"i32(i32,i32,i32)",
            "optimization":"clang-O2","private_output_import":"env.khan_wasm_output_v1"}});
    Ok(Runtime {
        archive,
        archive_sha256: archive_sha256.into(),
        fingerprint: sha256_hex(
            &serde_json::to_vec(&identity)
                .map_err(|_| error("runtime identity encoding failed"))?,
        ),
        clang,
        clang_sha256,
        linker,
        linker_sha256,
    })
}

pub(crate) fn package_physical_contract(
    package: &CheckedPackage,
    _limits: &ModuleLimits,
    identity: &BuildIdentity,
) -> Result<Vec<u8>, Diagnostic> {
    native::reject_cpu_checked(package.program())?;
    let target = Target::from_profile(identity.target())?;
    let physical = native::checked_shared_wasm_identity(package.program(), target.native())?;
    let runtime = runtime(target, &physical.target_triple, &physical.data_layout)?;
    physical_material(
        target,
        &physical.target_triple,
        &physical.data_layout,
        &physical.physical_layout_sha256,
        &runtime.fingerprint,
    )
}
fn physical_material(
    target: Target,
    triple: &str,
    layout: &str,
    physical: &str,
    runtime: &str,
) -> Result<Vec<u8>, Diagnostic> {
    serde_json::to_vec(&json!({"domain":"khan-shared-wasm-package-physical-v1",
        "abi_version":target.native().abi_id(),"target":target.native().target_name(),
        "triple":triple,"data_layout":layout,
        "physical_layout_sha256":physical,"runtime_fingerprint_sha256":runtime,
        "memory_pages":target.pages(),"stack_bytes":STACK_BYTES,"runtime_limits":limits()}))
    .map_err(|_| error("shared Wasm physical contract encoding failed"))
}

/// An authenticated source selection and exact compiled runtime, before linking.
pub struct Artifact {
    emission: native::SharedWasmEmission,
    runtime: Runtime,
    target: Target,
    contract: Value,
}
impl Artifact {
    pub fn llvm_ir(&self) -> &str {
        &self.emission.llvm_ir
    }
    pub fn contract_json(&self) -> Result<String, Diagnostic> {
        let text = serde_json::to_string(&self.contract)
            .map_err(|_| error("shared Wasm contract encoding failed"))?;
        if text.len() > MAX_MANIFEST {
            return Err(error("shared Wasm manifest budget exhausted"));
        }
        Ok(text)
    }
    /// Build both files under an owned staging directory, then install them.
    /// Source-output alias and captured-filesystem authority remain caller duties.
    pub fn write(&self, output: &Path) -> Result<(), String> {
        self.write_inner(output)
            .map_err(|d| format!("{}: {}", d.code, d.message))
    }
    fn write_inner(&self, output: &Path) -> Result<(), Diagnostic> {
        let filename = output
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| error("shared Wasm output requires a filename"))?;
        if filename.len() > 255
            || !filename.ends_with(".wasm")
            || !filename
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            || !filename
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            return Err(error("shared Wasm output requires an ASCII .wasm filename"));
        }
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let stage = BuildDirectory::new(parent)?;
        let ir = stage.0.join("program.ll");
        let module = stage.0.join(filename);
        let allow = stage.0.join("allowed-imports.txt");
        fs::write(&ir, self.llvm_ir())
            .map_err(|e| error(format!("cannot stage shared Wasm LLVM: {e}")))?;
        fs::write(&allow, "khan_wasm_output_v1\n")
            .map_err(|e| error(format!("cannot stage private import list: {e}")))?;
        self.runtime.verify()?;
        let memory = self.target.pages() * 65536;
        let mut command = Command::new(&self.runtime.clang);
        command
            .args([
                "--target=wasm32-unknown-unknown",
                "-mcpu=mvp",
                "-O2",
                "--no-wasm-opt",
                "-nostdlib",
                "-Wno-override-module",
            ])
            .arg(format!("--ld-path={}", self.runtime.linker.display()))
            .args(["-Wl,--no-entry", "-Wl,--stack-first", "-Wl,--export-memory"])
            .arg(format!("-Wl,-z,stack-size={STACK_BYTES}"))
            .arg(format!("-Wl,--initial-memory={memory}"))
            .arg(format!("-Wl,--max-memory={memory}"))
            .arg(format!("-Wl,--allow-undefined-file={}", allow.display()));
        if self.target == Target::Atomic {
            command.args([
                "-matomics",
                "-mbulk-memory",
                "-Wl,--shared-memory",
                "-Wl,--import-memory",
            ]);
            for name in [
                "__wasm_init_tls",
                "__tls_size",
                "__tls_align",
                "__stack_pointer",
            ] {
                command.arg(format!("-Wl,--export={name}"));
            }
        }
        for name in LIFECYCLE
            .iter()
            .copied()
            .chain(self.emission.entry_exports.values().map(String::as_str))
        {
            command.arg(format!("-Wl,--export={name}"));
        }
        command
            .arg(&ir)
            .arg(&self.runtime.archive)
            .arg("-o")
            .arg(&module);
        run(&mut command)?;
        self.runtime.verify()?;
        let linked_size = fs::metadata(&module)
            .map_err(|e| error(format!("cannot inspect linked shared Wasm: {e}")))?
            .len();
        if linked_size > MAX_MODULE as u64 {
            return Err(error("shared Wasm linked module budget exhausted"));
        }
        let linked =
            fs::read(&module).map_err(|e| error(format!("cannot read linked shared Wasm: {e}")))?;
        let mut bytes = cap_private_table(&linked)?;
        let contract = self.contract_json()?;
        let mut custom = Vec::with_capacity(contract.len() + 16);
        encode_u32(8, &mut custom);
        custom.extend_from_slice(b"khan.abi");
        custom.extend_from_slice(contract.as_bytes());
        bytes.push(0);
        encode_u32(
            u32::try_from(custom.len()).map_err(|_| error("shared Wasm contract overflow"))?,
            &mut bytes,
        );
        bytes.extend_from_slice(&custom);
        if bytes.len() > MAX_MODULE {
            return Err(error("shared Wasm final module budget exhausted"));
        }
        let mut manifest = self.contract.clone();
        manifest["module"] = json!({"path":filename,"sha256":sha256_hex(&bytes)});
        // Release gate (P009-T02): the shared profile's pinned contract and no build-host path. The standalone source name is bound
        // by the contract as given on the command line, so the whole-module host paths are the stage and runtime directories only.
        let mut host_paths = vec![stage.0.to_string_lossy().into_owned()];
        host_paths.extend(
            self.runtime
                .archive
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .filter(|p| p.len() >= 8),
        );
        crate::wasm_features::release_scan(
            &bytes,
            &manifest,
            &crate::wasm_features::ScanOptions {
                release: true,
                host_paths,
            },
        )
        .map_err(error)?;
        let manifest = serde_json::to_vec_pretty(&manifest)
            .map_err(|_| error("shared Wasm sidecar encoding failed"))?;
        if manifest.len() > MAX_MANIFEST {
            return Err(error("shared Wasm final manifest budget exhausted"));
        }
        fs::write(&module, bytes)
            .map_err(|e| error(format!("cannot stage linked shared Wasm: {e}")))?;
        let staged_manifest = module.with_extension("web.json");
        fs::write(&staged_manifest, manifest)
            .map_err(|e| error(format!("cannot stage shared Wasm sidecar: {e}")))?;
        fs::rename(&module, output)
            .map_err(|e| error(format!("cannot install shared Wasm: {e}")))?;
        fs::rename(&staged_manifest, output.with_extension("web.json"))
            .map_err(|e| error(format!("cannot install shared Wasm sidecar: {e}")))?;
        Ok(())
    }
}

fn select(
    eligible: &BTreeMap<String, String>,
    requested: &[(String, String)],
) -> Result<BTreeMap<String, String>, Diagnostic> {
    let defaults;
    let requested = if requested.is_empty() {
        defaults = eligible
            .keys()
            .map(|s| (s.clone(), s.clone()))
            .collect::<Vec<_>>();
        defaults.as_slice()
    } else {
        requested
    };
    let mut entries = BTreeMap::new();
    let mut physical = BTreeSet::new();
    for (name, alias) in requested {
        let internal = eligible.get(name).ok_or_else(|| {
            Diagnostic::new(
                "B008",
                "Wasm entry is not an original source entry in the permitted root surface",
                Span::default(),
            )
        })?;
        if alias.is_empty()
            || alias.len() > 128
            || !alias
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
            || !alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
        {
            return Err(error(
                "shared Wasm public names require 1..128 ASCII identifier bytes",
            ));
        }
        if entries.insert(alias.clone(), internal.clone()).is_some() || !physical.insert(internal) {
            return Err(error("duplicate shared Wasm public or physical entry"));
        }
    }
    if entries.is_empty() {
        return Err(error(
            "shared Wasm requires an explicit original source export or main entry",
        ));
    }
    Ok(entries)
}
fn sources(program: &CheckedProgram, standalone_name: &str) -> Result<Value, Diagnostic> {
    let witness = program
        .source_witness()
        .ok_or_else(|| error("shared Wasm requires exact original source provenance"))?;
    let mut sources = Vec::new();
    for (id, unit) in witness.raw_sources().enumerate() {
        let name = unit.source_id().unwrap_or(standalone_name);
        if id >= 4096 || name.is_empty() || name.len() > 4096 || name.contains('\0') {
            return Err(error(
                "shared Wasm original source metadata budget exhausted",
            ));
        }
        sources.push(json!({"id":id,"name":name,"sha256":sha256_hex(unit.text().as_bytes())}));
    }
    Ok(Value::Array(sources))
}
fn prepare(
    program: &CheckedProgram,
    source_name: &str,
    entries: &BTreeMap<String, String>,
    target: Target,
    package_hash: Option<&str>,
    compiler_sha256: &str,
) -> Result<Artifact, Diagnostic> {
    native::reject_cpu_checked(program)?;
    if !valid_digest(compiler_sha256) {
        return Err(error("shared Wasm requires exact compiler SHA-256"));
    }
    let emission = native::emit_checked_shared_wasm(program, entries, target.native())?;
    let runtime = runtime(target, &emission.target_triple, &emission.data_layout)?;
    let sources = sources(program, source_name)?;
    let source_contract = match package_hash {
        Some(hash) if valid_digest(hash) => hash.to_owned(),
        Some(_) => return Err(error("invalid authenticated shared source contract digest")),
        None => sha256_hex(&serde_json::to_vec(&json!({"domain":"khan-shared-wasm-standalone-source-v1",
            "compiler_sha256":compiler_sha256,"profile":program.profile().name(),"sources":sources,
            "entries":entries,"target":target.native().target_name(),"physical_layout_sha256":emission.physical_layout_sha256,
            "runtime_fingerprint_sha256":runtime.fingerprint,"runtime_limits":limits()}))
            .map_err(|_| error("shared Wasm source contract encoding failed"))?),
    };
    let mut functions = serde_json::Map::new();
    for (name, internal) in entries {
        let signature = program
            .signatures()
            .get(internal)
            .ok_or_else(|| error("missing checked shared Wasm signature"))?;
        functions.insert(name.clone(), json!({"export":emission.entry_exports[name],
            "inputs":signature.inputs.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "outputs":signature.outputs.iter().map(ToString::to_string).collect::<Vec<_>>(),"callable":true}));
    }
    let contract = json!({"schema_version":8,"kind":"khan-wasm-shared-package",
        "abi_version":target.native().abi_id(),"language_profile":program.profile().name(),
        "resource_mode":"compiled-rust-shared","feature_set":if target==Target::Atomic {"atomics-bulk-memory"} else {"mvp"},
        "target_contract":{"triple":emission.target_triple,"data_layout":emission.data_layout,
            "little_endian":true,"pointer_bits":32,"count_bits":32,"count_limit":2147483647,
            "handle_size":24,"handle_alignment":8,"family_mode":target.mode(),"artifact_version":2,
            "runtime_version":1,"allocator_version":1,"failure_version":1},
        "source_contract_sha256":source_contract,"physical_layout_sha256":emission.physical_layout_sha256,
        "runtime_fingerprint_sha256":runtime.fingerprint,"memory":{"initial_pages":target.pages(),
            "maximum_pages":target.pages(),"shared":target==Target::Atomic,"stack_bytes":STACK_BYTES},
        "runtime_limits":limits(),"sources":sources,"functions":functions});
    let artifact = Artifact {
        emission,
        runtime,
        target,
        contract,
    };
    artifact.contract_json()?;
    Ok(artifact)
}

pub fn prepare_standalone(
    program: &CheckedProgram,
    source_name: &str,
    requested: &[(String, String)],
    target: Target,
    compiler_sha256: &str,
) -> Result<Artifact, Diagnostic> {
    native::reject_cpu_checked(program)?;
    let witness = program
        .source_witness()
        .ok_or_else(|| error("shared Wasm requires original standalone source"))?;
    if witness.root_id().is_some() {
        return Err(Diagnostic::new(
            "B008",
            "package source cannot use standalone Wasm entry authority",
            Span::default(),
        ));
    }
    let eligible = program
        .program()
        .functions
        .iter()
        .filter(|f| {
            witness.declaration(&f.name).is_some() && (!requested.is_empty() || f.name == "main")
        })
        .map(|f| (f.name.clone(), f.name.clone()))
        .collect();
    let entries = select(&eligible, requested)?;
    prepare(
        program,
        source_name,
        &entries,
        target,
        None,
        compiler_sha256,
    )
}

pub fn prepare_package(
    snapshot: &PackageSnapshot,
    package: &CheckedPackage,
    requested: &[(String, String)],
) -> Result<Artifact, Diagnostic> {
    native::reject_cpu_checked(package.program())?;
    let hash = snapshot.shared_wasm_source_contract_sha256(package)?;
    let identity = snapshot.shared_wasm_identity();
    let target = Target::from_profile(identity.target())?;
    let eligible = package
        .symbols()
        .iter()
        .filter(|s| {
            s.source_id == package.root()
                && !s.foreign
                && (s.public || s.name == "main")
                && package
                    .program()
                    .signatures()
                    .contains_key(&s.internal_name)
        })
        .map(|s| (s.name.clone(), s.internal_name.clone()))
        .collect();
    let entries = select(&eligible, requested)?;
    let artifact = prepare(
        package.program(),
        package.root(),
        &entries,
        target,
        Some(hash),
        identity.compiler_sha256(),
    )?;
    let physical = physical_material(
        target,
        &artifact.emission.target_triple,
        &artifact.emission.data_layout,
        &artifact.emission.physical_layout_sha256,
        &artifact.runtime.fingerprint,
    )?;
    if snapshot.shared_wasm_physical_sha256() != Some(sha256_hex(&physical).as_str()) {
        return Err(error("prepared shared Wasm physical contract drifted"));
    }
    Ok(artifact)
}

struct BuildDirectory(PathBuf);
impl BuildDirectory {
    fn new(parent: &Path) -> Result<Self, Diagnostic> {
        for _ in 0..64 {
            let serial = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".khan-shared-wasm-{}-{serial}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(error(format!(
                        "cannot create owned shared Wasm staging directory: {e}"
                    )));
                }
            }
        }
        Err(error("shared Wasm staging directory allowance exhausted"))
    }
}
impl Drop for BuildDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn decode_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, Diagnostic> {
    let mut value = 0u32;
    for shift in (0..35).step_by(7) {
        let byte = *bytes
            .get(*cursor)
            .ok_or_else(|| error("truncated linked Wasm integer"))?;
        *cursor += 1;
        if shift == 28 && byte & 0xf0 != 0 {
            return Err(error("linked Wasm integer overflow"));
        }
        value |= u32::from(byte & 127) << shift;
        if byte & 128 == 0 {
            return Ok(value);
        }
    }
    Err(error("linked Wasm integer overflow"))
}
fn encode_u32(mut value: u32, output: &mut Vec<u8>) {
    loop {
        let byte = (value & 127) as u8;
        value >>= 7;
        output.push(byte | if value != 0 { 128 } else { 0 });
        if value == 0 {
            break;
        }
    }
}
/// Give LLVM's private callback table an explicit static maximum before hashing.
fn cap_private_table(input: &[u8]) -> Result<Vec<u8>, Diagnostic> {
    if input.len() > MAX_MODULE || input.get(..8) != Some(b"\0asm\x01\0\0\0") {
        return Err(error("invalid or oversized linked shared Wasm module"));
    }
    let mut output = Vec::with_capacity(input.len() + 16);
    output.extend_from_slice(&input[..8]);
    let mut cursor = 8;
    let mut seen_table = false;
    while cursor < input.len() {
        let id = input[cursor];
        cursor += 1;
        let length = decode_u32(input, &mut cursor)? as usize;
        let end = cursor
            .checked_add(length)
            .filter(|end| *end <= input.len())
            .ok_or_else(|| error("truncated linked Wasm section"))?;
        let payload = &input[cursor..end];
        output.push(id);
        if id == 4 {
            if seen_table {
                return Err(error("duplicate linked Wasm table section"));
            }
            seen_table = true;
            let mut position = 0;
            let count = decode_u32(payload, &mut position)?;
            if count > 1 {
                return Err(error(
                    "shared Wasm requires at most one private callback table",
                ));
            }
            let mut table = Vec::new();
            encode_u32(count, &mut table);
            if count == 1 {
                if payload.get(position) != Some(&0x70) {
                    return Err(error("shared Wasm callback table must be funcref"));
                }
                position += 1;
                let flags = decode_u32(payload, &mut position)?;
                if flags > 1 {
                    return Err(error("unsupported shared Wasm callback table limits"));
                }
                let minimum = decode_u32(payload, &mut position)?;
                let maximum = if flags == 1 {
                    decode_u32(payload, &mut position)?
                } else {
                    minimum
                };
                if minimum > 65536 || maximum < minimum || maximum > 65536 {
                    return Err(error("shared Wasm callback table budget exhausted"));
                }
                table.push(0x70);
                table.push(1);
                encode_u32(minimum, &mut table);
                encode_u32(maximum, &mut table);
            }
            if position != payload.len() {
                return Err(error("invalid linked Wasm callback table section"));
            }
            encode_u32(table.len() as u32, &mut output);
            output.extend_from_slice(&table);
        } else {
            encode_u32(length as u32, &mut output);
            output.extend_from_slice(payload);
        }
        cursor = end;
    }
    Ok(output)
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    #[test]
    fn flattened_package_program_cannot_publish_private_source_through_standalone_api() {
        let source = crate::modules::ModuleSource {
            id: "root".into(),
            name: "root".into(),
            text: "module root; pub fn main() effects [] {} fn hidden()->i64 effects [] {7}".into(),
            imports: BTreeMap::new(),
        };
        let package = crate::modules::compile_package(
            "root",
            &[source],
            &ModuleLimits {
                language_profile: crate::check::LanguageProfile::SharedOwnershipExperiment0,
                ..Default::default()
            },
        )
        .unwrap();
        let hidden = package
            .symbols()
            .iter()
            .find(|symbol| symbol.name == "hidden")
            .unwrap();
        let failure = prepare_standalone(
            package.program(),
            "spoofed-standalone",
            &[(hidden.internal_name.clone(), "leaked_private".into())],
            Target::Local,
            &"a".repeat(64),
        )
        .err()
        .expect("package origin must retain its public entry boundary");
        assert_eq!(failure.code, "B008");
    }
}
